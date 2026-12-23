# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- M5 done 2026-12-10 (poweroff, install check, live idle and poweroff checks); M1–M4 done. v0.2.0 is the first release with every milestone.
- v0.2.1 (2026-12-10): B1, Ctrl-Z suspends a wrapped session (the leader, D24).
- M6 done 2026-12-10: the account policy (`specs/accounts.md`, Implemented, D25); released as v0.3.0.
- M7 done 2026-12-11: a weekly threshold apart from the 5-hour one (D26); released as v0.4.0.
- v0.4.1 (2026-12-22, D27): cancelled compactions, bare `/compact`, a turn before the continue message.
- Unreleased on `main` (2026-12-23, D28): no stale wake or retry message.
- Design: `specs/autopilot.md` (Implemented). Decisions D1–D28. Backlog: B2 (auto-continue from `--settings`: answered at the first real limit, D19), B3 (retype a lost command: waits for a real drop, D23). B4 answered by the M6 live run. B5, B6: two wrapped sessions and an account switch.
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12); `scripts/install-check TAG` runs the README's install line in a clean shell.

## In flight

- M8, coordinated switch: branch `m8-coordinated-switch`, `plans/milestones/M8-coordinated-switch.md`, spec `specs/switching.md` (D29).

## Next

1. No milestone open: the next comes from the user. At the first real usage limit: check the log for `StopFailure` with `rate_limit` (B2, D19).
2. B3 waits for a real `got no reaction` in a wrapper log (D23).

## Waiting on the user

- None.
