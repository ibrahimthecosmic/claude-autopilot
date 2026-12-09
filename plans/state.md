# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- M5 done 2026-12-10 (poweroff, install check, live idle and poweroff checks); M1–M4 done. v0.2.0 is the first release with every milestone.
- v0.2.1 (2026-12-10): B1, Ctrl-Z suspends a wrapped session (the leader, D24).
- M6 open (2026-12-10): account policy, branch `m6-account-policy`, tasks in `plans/milestones/M6-account-policy.md`, spec `specs/accounts.md` (Accepted, D25).
- Design: `specs/autopilot.md` (Implemented). Decisions D1–D25. Backlog: B2 (auto-continue from `--settings`: answered at the first real limit, D19), B3 (retype a lost command: waits for a real drop, D23), B4 (the dialog answer live: pair 2 ↔ 4 approved, waits for usage figures that make the wrapper pick it).
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12); `scripts/install-check TAG` runs the README's install line in a clean shell.

## In flight

- M6: T1–T8 done; left: `scripts/check --all`, then the live switch-back run (waits for the user: it moves every session).

## Next

1. At the first real usage limit: check the log for `StopFailure` with `rate_limit` (B2, D19).
2. B4 when account 4's highest window is above account 2's: `scripts/live-check --warn-at N switch`.
3. B3 waits for a real `got no reaction` in a wrapper log (D23).

## Waiting on the user

- None.
