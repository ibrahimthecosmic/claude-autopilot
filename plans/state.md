# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- M4 done 2026-12-09 (usage limits, account switching, the account-move dialog; live switch checked). M3, M2, M1 done; v0.1.0 released (M1 only).
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D20. Backlog: B1 (Ctrl-Z), B2 (auto-continue from `--settings`: answered at the first real limit, D19), B3 (transcript check before a retype).
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12).

## In flight

- None.

## Next

1. M5 (poweroff, install, release): open it with the `milestone` skill.
2. At the first real usage limit: check the log for `StopFailure` with `rate_limit` (B2, D19).

## Waiting on the user

- Pushing: `main` (after the M4 merge) carries 836f4e1, 27f6ca5 and M4; nothing is pushed yet.
- A live run of the wrapper answering the dialog needs an unapproved pair (4 → 1 is approved now): a switch to another account, which the user has not approved.
