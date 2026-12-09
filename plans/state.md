# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- M5 (poweroff, install, release) in progress on `m5-release`: `plans/milestones/M5-release.md`.
- M4 done 2026-12-09 (usage limits, account switching, the account-move dialog; live switch checked). M3, M2, M1 done; v0.1.0 released (M1 only).
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D22. Backlog: B1 (Ctrl-Z), B2 (auto-continue from `--settings`: answered at the first real limit, D19), B3 (transcript check before a retype), B4 (the dialog answer live, at M5).
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12).

## In flight

- M5: T1–T5 done (poweroff built; 0.2.0, README, install-check); T6: idle and poweroff live checks passed; B4 waits for the user's target account.

## Next

1. M5 T2–T6, then close: push and tag v0.2.0 only with the user's go-ahead.
2. At the first real usage limit: check the log for `StopFailure` with `rate_limit` (B2, D19).

## Waiting on the user

- B4 at M5: a live switch to an unapproved pair needs the user to approve the target account.
