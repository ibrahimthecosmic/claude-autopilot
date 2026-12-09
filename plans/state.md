# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- Milestone: M1 (pass-through wrapper and probes), `plans/milestones/M1-passthrough.md`, branch `m1-passthrough` (not pushed). T1–T4 done: spec reviewed and Accepted, pty pass-through with 13 tests.
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D10. Backlog: B1 (Ctrl-Z).
- Repository on GitHub, private: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`.

## In flight

- None.

## Next

1. M1 T5/T6: probes in a live Claude Code session (scratch project): typed `/compact` submission, line-clear key, `--settings` hook merging and status line override, sandbox socket access. Each result → a D-entry; spec updated where a probe disagrees.
2. M1 T7: live check of the wrapper in a real terminal (the user runs it).

## Waiting on the user

- Go-ahead to drive a live `claude` in a scratch folder for the T5/T6 probes (uses a little of the user's quota).
- Whether to push `m1-passthrough` (pushing a branch costs no CI minutes: CI runs on main only).
- Outside this repo: whether to `git init` agentic-workflow, and to change its template default `CONTEXT_WINDOW` from 400000 to 1000000.
