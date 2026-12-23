# M8 — Coordinated switch

Status: Done 2026-12-23 · Branch: `m8-coordinated-switch` (merged) · Opened 2026-12-23

## Goal
Wrapped sessions compact before any of them switches the account, and each
learns of another's switch (B5, B6). Contract: `specs/switching.md`.

## Exit gate
`scripts/check --all` green with every `specs/switching.md` Acceptance
test; live, with the user's go-ahead: two wrapped sessions, one switch.

## Tasks
- [x] T1 `--then stop` — done when its test passes; touches core
- [x] T2 Peer state in the planner: want, ready, hold, asks, deadline —
  done when the `it::gather` core tests pass; touches core
- [x] T3 Switch record: account, dialog, shared bound (B5, B6) — done when
  its two core tests pass; touches core
- [x] T4 Peer files, locks, inotify, wired to the planner — done when
  `two_sessions_compact_then_one_switch` passes; touches both crates
- [x] T5 Close: README, `scripts/check --all`, live check, state

## Notes
- Each task updates `specs/autopilot.md` where it changes behaviour.

## Outcome
Sessions gather before a switch and learn of one made by another wrapper
(D29); `--then stop`; B5 and B6 closed. Gate: the steps of `scripts/check
--all` green, run in parallel, 253 tests (`.tmp/logs/part{1,2,3}-latest.log`,
`rel-*-latest.log`); live, `scripts/live-check --warn-at 60 two` passed
(`.tmp/logs/live-two-20261223T095248Z.log`). Not seen live: a second session
large enough to be asked to compact, and the account-move dialog in it (no
dialog came up); both are covered by tests with a fake claude only.
