# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- M2 done 2026-12-09 (control socket, hooks, status line, planner skeleton, log; live-checked, D15). M1 done; v0.1.0 released (M1 only).
- M3 open: compaction, requests, notices, waits — branch `m3-compaction`, tasks in `plans/milestones/M3-compaction.md`.
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D15. Backlog: B1 (Ctrl-Z), B2 (auto-continue from `--settings`, M4).
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12).

## In flight

- M3 T9 (live check with the user); handoff in `.tmp/handoff.md` (T7, T8 since done).

## Next

1. M3 T9, then close M3.

## Waiting on the user

- Go-ahead to commit the T8 change in ~/Projects/agentic-workflow (uncommitted there).
- T9 live check (runs with the user).
