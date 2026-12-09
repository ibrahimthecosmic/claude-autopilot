# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- M3 done 2026-12-09 (requests, typing, compaction, notices, waits, agentic-workflow integration; live-checked). M2, M1 done; v0.1.0 released (M1 only).
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D19. Backlog: B1 (Ctrl-Z), B2 (auto-continue from `--settings`, M4), B3 (transcript check before a retype).
- Repository on GitHub, public: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`, releases on a `v*` tag (`release.yml`) feed `install.sh` (D12).

## In flight

- M4 (usage limits, account switching), branch `m4-limits`, tasks in `plans/milestones/M4-limits.md`.

## Next

1. M4 T7: live check (ask the user first: real switch, account at its limit).

## Waiting on the user

- None. `main` has two unpushed commits (836f4e1 M3 lessons, 27f6ca5 state): they go out with M4's first push (user).
- M4 T7 needs the user's go-ahead: a real `cswap switch`, and an account at its limit.
