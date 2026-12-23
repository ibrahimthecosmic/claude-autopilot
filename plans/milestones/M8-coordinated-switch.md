# M8 — Coordinated switch

Status: In progress · Branch: `m8-coordinated-switch` · Opened 2026-12-23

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
- [ ] T5 Close: README, `scripts/check --all`, live check, state

## Notes
- T5: README done; the release lane's steps green 2026-12-23, run in parallel
  (`.tmp/logs/part{1,2,3}-latest.log`, `rel-*-latest.log`). Left: `scripts/live-check
  --warn-at N two` (needs the user's go-ahead), then merge.
- Each task updates `specs/autopilot.md` where it changes behaviour.
