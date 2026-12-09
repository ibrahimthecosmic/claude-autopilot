# M4 — Usage limits: quota notices, account check, switch, reset waits

Status: Done 2026-12-09 · Branch: `m4-limits` · Opened 2026-12-09

## Goal
Usage limits: quota notices, account check, cswap switch, reset waits,
rate-limit fallback. Before the current account's 5-hour or weekly window
runs out, Claude is told, hands off and compacts; the wrapper then
switches to an account with quota left, or waits for the soonest reset,
and continues. A limit hit without a handoff is handled in the order
switch (or wait), compact, continue.

## Exit gate
e2e with a fake cswap covering every branch; live: a real `cswap switch`
mid-session takes effect on the next message; probe: `StopFailure(rate_limit)`
fires with `autoContinueAtUsageLimit: false` (D11).

## Tasks
- [x] T1 Spec gaps found at opening, fixed (`spec` skill), a D-entry where a choice was made: how the current account is known (start read, and `cswap status --json --offline` again at each account check, replacing the "figures stop matching" rule; foreign switches logged from it); cswap commands as child processes (timeouts, output cap, failure → failure notice); the switch lock taken without blocking the loop; the quota notice text; the messages typed after a switch and after a limit wait; a limit wait with `--then wait`; "right after a switch"; transient-retry reset; the keys M4 reads (`QUOTA_WARN_AT`, `RESET_MARGIN`, `CSWAP`); `status` shows the account and any limit wait; Acceptance names M4's tests — done when the spec says so; touches `specs/`, `plans/decisions.md`.
- [x] T2 Core: cswap output read (`list --json` schemaVersion 1, `status --json`) and the account choice (available: not current, `usageStatus` ok, every window < `QUOTA_WARN_AT`; lowest maximum window, ties lowest slot; none → earliest available-at, the current account from its snapshot; none computable → failure); `QUOTA_WARN_AT`, `RESET_MARGIN`, `CSWAP` in the configuration — done when unit tests cover each rule; touches `claude-autopilot-core`.
- [x] T3 Core: the quota notice (keyed by account, window and `resets_at` to the minute; text; held and cleared as the context notice) and exhaustion (counted snapshots after a switch; a `rate_limit` failure since the last reset) — done when unit tests cover each; touches `claude-autopilot-core`.
- [x] T4 Core: the account check in the planner after a typed compaction, before the continue message: `cswap` actions and their results as inputs; switch then continue; none available → limit wait (Waiting, wall clock to available-at + `RESET_MARGIN`) then continue; caps (6 switches an hour, 3 cycles); `authentication_failed` right after a switch → switch back; `status` shows the account and any limit wait — done when unit tests cover each; touches `claude-autopilot-core`.
- [x] T5 Core: a limit hit without a handoff (`StopFailure(rate_limit)` → account check → `/compact` with the pending or fallback instructions → continue) and other failures (transient: retry message after 1, 5, 15 min, then a failure notice; the rest logged) — done when unit tests cover each; touches `claude-autopilot-core`.
- [x] T6 Binary: cswap run as non-blocking children (pipe and pidfd polled, timeout, output cap), the switch lock, the current account read at start, `CSWAP` pointed at a fake in the harness for every test; e2e with a fake cswap covering every branch (notice → compact → switch → continue; none available → wait → continue; `rate_limit` → switch → compact → continue; cswap failing → failure notice) — done when the tests named in the spec pass; touches `claude-autopilot`.
- [x] T7a Probe the account-move dialog (asks nothing new: the user approved switching 4 → 1 and back): capture the raw pty bytes of its first draw, of each Down key and of Enter on "Continue, and don't ask again" (pair 4 → 1 is not yet approved; answering it approves it, as D20 wants); and whether Claude Code then sends the message that raised it (a `UserPromptSubmit`) or drops it — done when D20's matcher can be specified from bytes, not guesses; touches nothing tracked (scratchpad).
- [x] T7b Spec and build the dialog answer (D20): spec "Limits" (when the wrapper reads the screen, what it matches, the keys, the bound, what happens to the swallowed message), a pure matcher in the core, the relay feeding pty output to it only while armed, e2e with the fake claude drawing the dialog — done when the tests named in the spec pass; touches `specs/`, both crates. A terminal-emulator crate would be a heavy dependency: ask first.
- [x] T7 Live check (asks the user first: a real switch moves every session of the user's to the other account, and the probe needs an account at its limit): a real `cswap switch` mid-session takes effect on the next message; `StopFailure(rate_limit)` fires with `autoContinueAtUsageLimit: false`, which answers B2; a `scripts/live-check` phase for it; README "Status" updated.

## Notes
- Probe at opening (cswap 0.3.2): `list --json` has `schemaVersion` 1, `activeAccountNumber`, `accounts[].{number, active, usageStatus, usage.fiveHour|sevenDay.{pct, resetsAt, resetsInSeconds}}`; `resetsAt` may be `null`; `usageStatus` is `ok` when fetched, `stale` with `--offline`. `status --json --offline` gives `schemaVersion` and `activeAccountNumber` only. Slot numbers have gaps. cswap's help: on Linux Claude Code re-reads its credentials file, so a switch applies on the next message.
- Tests must never run the real cswap: it is per user, so a switch in a test moves the user's own sessions (`pitfalls`: tests never touch the user's directories). The harness sets `CSWAP` before the wrapper reads it.
- T3: limits live in `planner/limits.rs` (`Limits`: account, counting, counted windows, `rate_limited`, raised keys). `Planner::start()` returns `Action::Cswap(Cswap::Status)`; results come back as `Input::Cswap(cmd, Result<stdout, why>)`, parsed in the core. The binary logs `Action::Cswap` without running it until T6; the harness sets `CSWAP` to a missing path. Found while testing: a switch must clear the old account's quota notice (spec updated). The `rate_limit` mark clears on a completed turn, not on low figures (spec updated: a limit outside the two windows leaves them low).
- T4: the check is `planner/check.rs`. It and a limit wait only hold typing (`limits_hold` in `try_type`): the continue, a wake or a `/compact` is queued as before and typed once neither holds. The lock is `Action::Lock` → `Input::Locked(bool)`, retried on `Timer::Lock`; `Action::Unlock` releases it. A limit wait shares `Timer::Wall` with the wait (`on_wall` takes the nearer). The binary only logs `Lock`/`Unlock`/`Cswap` until T6. T5 starts the check on `StopFailure(rate_limit)` with the fallback request pending.
- T5: `planner/failures.rs`: `StopFailure(rate_limit)` sets the fallback request when none is pending and starts the check; while Compacting it puts the active request back and does the same (no failure notice). Transient retries use `Timer::Retry` and `next_message`. A limit wait's end drops the counted figures (they predate the reset), else the compaction that follows would find the account exhausted again.
- T6: `src/cswap.rs`: `Running` (one child at a time; stdout non-blocking and its pidfd polled by the relay; deadline in `Control::timeout`), `SwitchLock` (`flock` NB on `<runtime dir>/switch.lock`). `control.rs` `perform` runs the planner's actions (also `Planner::start` at startup); inputs they produce are fed after. The e2e tests share `compaction.rs`'s helpers; the fake cswap keeps its active account in a file and records calls.
- T7: first live switch run: the wrapper compacted, switched 4 → 1, typed the continue once; Claude Code showed the account-move dialog on submit, so no turn ran (D20). In the raw pty output the dialog's email lines had characters missing (the renderer skips unchanged cells): match on bytes the probe shows, not on screen text guessed from one capture.
- T7a: two dialogs, not one (D20 "Probed"); Down/Up are `ESC [ B`/`ESC [ A`;
  each key redraws only changed cells, so match on a screen grid, not on
  bytes; the held message is sent by Claude Code after the second Enter.
  Pair 4 → 1 is now approved (3 approved pairs): T7's live rerun needs an
  unapproved pair to see the dialog again, or shows none for 4 → 1.
  Probe script and captures (untracked): `.tmp/m4-switch-run/probe_dialog.py`, `probe2/`.
- T7b: the screen (`core::screen`) is fed all output from the relay; the
  planner hears `Input::Output` only while armed and reads the screen via
  `Action::ReadScreen` after 300 ms quiet. Emails come from `cswap list`
  (`Account.email`). e2e draws the dialogs from a bash script in raw mode.
- T7: `scripts/live-check --warn-at 25 switch` passed
  (`.tmp/logs/live-switch-20261209T173159Z.log`): 4 → 1, continued, new
  figures, switched back. Pair 4 → 1 was approved by then, so no dialog;
  the dialog answer is live-proven only by the T7a probe's keys. The
  `StopFailure(rate_limit)` probe waits for a real limit (D19, B2).

## Outcome

Landed: quota notices from the status line; the account check after a
typed compaction and on a limit failure (cswap children with time limits,
the per-user switch lock, bounds of 6 switches an hour and 3 cycles);
limit waits to the earliest reset; the limit-hit flow (switch or wait,
then `/compact`, then continue); transient-failure retries; switching
back after an authentication failure; and the answer to Claude Code's
account-move dialog (D20) over a screen grid of the session's output.

Exit gate: e2e with a fake cswap for every branch, `scripts/check --all`
(`.tmp/logs/check-all-20261209T173326Z.log`, 169 tests); live switch, `scripts/live-check
--warn-at 25 switch` PASSED (`.tmp/logs/live-switch-20261209T173159Z.log`).
The `StopFailure(rate_limit)` probe is deferred to the first real limit
(user, D19); B2 stays open for it. The wrapper's own answer to the
dialog is proven end to end with the fake claude and live only by the
T7a probe's keys: pair 4 → 1 was approved by the time of the live run.
