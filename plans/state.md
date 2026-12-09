# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- M5 done 2026-12-10 (poweroff, install check, live idle and poweroff checks); M1–M4 done. v0.2.0 is the first release with every milestone.
- Design: `specs/autopilot.md` (Implemented). Decisions D1–D22. Backlog: B1 (Ctrl-Z), B2 (auto-continue from `--settings`: answered at the first real limit, D19), B3 (transcript check before a retype), B4 (the dialog answer live: pair 2 ↔ 4 approved, waits for usage figures that make the wrapper pick it).
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12); `scripts/install-check TAG` runs the README's install line in a clean shell.

## In flight

- None.

## Next

1. At the first real usage limit: check the log for `StopFailure` with `rate_limit` (B2, D19).
2. B4 when account 4's highest window is above account 2's: `scripts/live-check --warn-at N switch`.
3. Backlog: B1, B3.

## Waiting on the user

- Push the switch-lock test fix (a1b6b53, local on main): CI failed on the M5 merge (run 48371690959) on that flaky test; v0.2.0 itself is released and install-checked.
