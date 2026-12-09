# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- M1 (pass-through wrapper and probes) done and merged into main: `claude-autopilot` passes Claude Code through under a pty (live-checked); probe results in D11.
- Next milestone: M2 (control socket, hooks, status line pass-through, planner skeleton, log), see `plans/roadmap.md`. Not opened yet.
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D11. Backlog: B1 (Ctrl-Z).
- Repository on GitHub, private: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`.

## In flight

- None.

## Next

1. Open M2 (`milestone` skill): branch `m2-<slug>`, task file, task list checked against the spec.

## Waiting on the user

- Go-ahead to push main (runs CI once) and delete the remote `m1-passthrough` branch.
