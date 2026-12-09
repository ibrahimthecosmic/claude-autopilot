# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- Milestone: M2 (control socket, hooks, status line, planner skeleton, log), `plans/milestones/M2-control-socket.md`, branch `m2-control-socket`. T1 done (spec gaps, D13); T2 next.
- M1 done (pass-through, live-checked); v0.1.0 released.
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D13. Backlog: B1 (Ctrl-Z).
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12).

## In flight

- None.

## Next

1. M2 T2: core protocol messages, hook and snapshot parsing, planner skeleton (adds serde_json).

## Waiting on the user

- None.
