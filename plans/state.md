# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- Milestone: M2 (control socket, hooks, status line, planner skeleton, log), `plans/milestones/M2-control-socket.md`, branch `m2-control-socket`. T1–T6 and T8 done (spec gaps D13; core protocol and planner; socket, log, timers in the loop; the wrapper's `--settings` file and the user's status line; client subcommands; e2e with a fake claude; T8 live check passed). T7: two of three probes done (D15).
- M1 done (pass-through, live-checked); v0.1.0 released.
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D15. Backlog: B1 (Ctrl-Z).
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12).

## In flight

- None.

## Next
1. Finish T7 once the user decides on `autoContinueAtUsageLimit`, then close M2 (`scripts/check --all`, merge; push only with the user's go-ahead).

## Waiting on the user

- `autoContinueAtUsageLimit: false` from `--settings`: not visible in `/config`, so unverified. Proposed: a backlog item to verify it in M4 at a real usage limit, and T7 closes with the two probes done.
