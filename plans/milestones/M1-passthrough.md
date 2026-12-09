# M1 — Pass-through wrapper and probes

Status: Done 2026-12-09 · Branch: `m1-passthrough` · Opened 2026-12-09

## Goal
`claude-autopilot` runs the real claude under a pty and is indistinguishable
from it (I1); and the three facts the rest of the design rests on are
measured, not assumed.

## Exit gate
pty tests with a fake claude green (`scripts/check`); live: `claude-autopilot`
in a real terminal runs Claude Code normally (resize, Ctrl-C, exit code);
probe results recorded as D-entries: how a typed `/compact` submits, whether
`--settings` hooks merge with project hooks, whether a `--settings` status
line overrides the user's.

## Tasks
- [x] T1 Review `specs/autopilot.md` adversarially (`spec` skill), fix it, set Accepted — done when the index says Accepted.
- [x] T2 Spawning under a pty — done when a fake claude (a test binary that echoes args, isatty, window size and exits with a code) sees a tty, its args, the size, and the wrapper exits with its code; touches `claude-autopilot`. `unsafe` for `pre_exec`: one audited exception (D7).
- [x] T3 Terminal: raw mode with restore on every exit path, `SIGWINCH` resize, forwarded `SIGHUP`/`SIGTERM`, exit status 128+signal — done when tests cover each; touches `claude-autopilot`.
- [x] T4 Direct exec for non-interactive invocations and `CLAUDE_AUTOPILOT=off`; real-binary lookup skipping itself — done when tests cover each rule in the spec; touches both crates (the rule is pure: core).
- [x] T5 Probe typing into a live session, record in a D-entry: the bytes and delay that submit `/compact` (and that a custom `/compact-*` command does not capture it); the line-clear key for a half-typed line; whether a typed `/compact` fires `UserPromptSubmit`; Vim mode's field in the snapshot.
- [x] T6 Probe settings, record in a D-entry: `--settings` hooks with project hooks — do both run (else switch the spec to `--plugin-dir`)? Does a `--settings` `statusLine` override the user's? With `autoContinueAtUsageLimit: false`, does `StopFailure(rate_limit)` fire (needs a limited account: may move to M4)? Can a sandboxed Bash connect to the socket with the allowlist entry? Does background shell completion fire `UserPromptSubmit`?
- [x] T7 Live check in a real terminal (resize, Ctrl-C, `/exit` code); README "Status" updated.

## Notes
- Ctrl-Z cannot suspend the session (orphaned process group, as under tmux): B1; T3's suspend part moved there.
- Probes T5/T6 need a real Claude Code session; run them in a scratch project, not in a real one.
- Claude Code version at design time: 2.1.340.
- T5/T6 results: D11. Not probable here and moved: sandboxed Bash reaching the socket → M2; `StopFailure(rate_limit)` → M4.

## Outcome
- Landed: `specs/autopilot.md` Accepted; pty pass-through wrapper (spawn, raw mode with restore, resize, forwarded signals, exit status, direct exec, real-binary lookup) with 13 tests; probe results in D11.
- Live check (user, real terminal): resize, Ctrl-C and the `/exit` code all behave as with plain `claude`. Ctrl-Z does not suspend (B1).
- Release lane: `scripts/check --all` green, logs `.tmp/logs/check-*-20261209T1354*.log` (13 tests passed, `cargo deny` ok).
- Follow-up: B1 (Ctrl-Z). Probes moved on: sandboxed Bash reaching the socket → M2; `StopFailure(rate_limit)` → M4.
