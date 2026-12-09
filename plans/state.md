# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- Milestone: M2 (control socket, hooks, status line, planner skeleton, log), `plans/milestones/M2-control-socket.md`, branch `m2-control-socket`. T1–T4 done (spec gaps D13; core protocol and planner; socket, log, timers in the loop; the wrapper's `--settings` file and the user's status line; client subcommands; e2e with a fake claude); T7 next.
- M1 done (pass-through, live-checked); v0.1.0 released.
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D14. Backlog: B1 (Ctrl-Z).
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12).

## In flight

- None.

## Next

1. M2 T7: probe in a real wrapped session (sandboxed Bash reaches the socket; `autoContinueAtUsageLimit` from `--settings`; the statusLine shell), recorded as a D-entry.
2. M2 T8: the user's live check.

## Waiting on the user

- None.
