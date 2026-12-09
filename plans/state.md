# State

What is true now, and nothing else. Every session reads it
(`scripts/orient` prints it). At most 60 lines (checked). Delete what stops
being true: history lives in git, `plans/decisions.md` and `plans/archive/`.

## Now

- Milestone: M1 (pass-through wrapper and probes), `plans/milestones/M1-passthrough.md`, branch `m1-passthrough` (pushed; CI runs on main only). T1–T6 done: spec Accepted, pty pass-through with 13 tests, live probes recorded in D11.
- Design: `specs/autopilot.md` (Accepted). Decisions D1–D11. Backlog: B1 (Ctrl-Z).
- Repository on GitHub, private: ibrahimthecosmic/claude-autopilot; CI in `.github/workflows/ci.yml`.

## In flight

- None.

## Next

1. M1 T7: live check of the wrapper in a real terminal (the user runs `cargo install --path crates/claude-autopilot --locked`, then `claude-autopilot` in a project: resize, Ctrl-C, `/exit`).
2. Close M1 (`scripts/check --all`, merge to main; pushing main runs CI once).

## Waiting on the user

- T7 live check.
