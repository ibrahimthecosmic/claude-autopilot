# M1 — Pass-through wrapper and probes

Status: In progress · Branch: `m1-passthrough` (open at T2) · Opened 2026-12-09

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
- [ ] T1 Review `specs/autopilot.md` adversarially (`spec` skill), fix it, set Accepted — done when the index says Accepted.
- [ ] T2 Spawning under a pty — done when a fake claude (a test binary that echoes args, isatty, window size and exits with a code) sees a tty, its args, the size, and the wrapper exits with its code; touches `claude-autopilot`. Decide first (D-entry, ask the user): the workspace forbids `unsafe`, and making the pty slave the controlling terminal needs `setsid` + `TIOCSCTTY` in `pre_exec` (unsafe). Options: (a) `unsafe_code = "deny"` with one audited `#[allow]` in the pty module; (b) the `portable-pty` crate (safe API, heavier); (c) spawn through util-linux `setsid --ctty`. Leaning (a).
- [ ] T3 Terminal: raw mode with restore on every exit path, `SIGWINCH` resize, forwarded `SIGHUP`/`SIGTERM`, exit status 128+signal — done when tests cover each; touches `claude-autopilot`.
- [ ] T4 Direct exec for non-interactive invocations and `CLAUDE_AUTOPILOT=off`; real-binary lookup skipping itself — done when tests cover each rule in the spec; touches both crates (the rule is pure: core).
- [ ] T5 Probe: typing `/compact` into a live session — record the byte sequence and delay that submit it, in a D-entry.
- [ ] T6 Probe: `--settings` with hooks in a project that has hooks — do both run? With a `statusLine` — does it override the user's? Record in a D-entry; if hooks replace, switch the spec to `--plugin-dir`.
- [ ] T7 Live check in a real terminal (resize, Ctrl-C, `/exit` code); README "Status" updated.

## Notes
- Probes T5/T6 need a real Claude Code session; run them in a scratch project, not in a real one.
- Claude Code version at design time: 2.1.340.
