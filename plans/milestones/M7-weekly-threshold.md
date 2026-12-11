# M7 — Weekly threshold

Status: Done 2026-12-11 · Branch: `m7-weekly-threshold` (merged) · Opened 2026-12-11

## Goal
A threshold for the weekly (7-day) window set apart from the 5-hour one:
`QUOTA_WEEKLY_WARN_AT` in the configuration, `weekly=N` on the policy
file's account and `default` lines, and on the accounts screen. Unset, the
weekly threshold is the one `warn=` / `QUOTA_WARN_AT` gives, so existing
setups behave as before (D26).

## Exit gate
`scripts/check --all` green with every new `specs/accounts.md` Acceptance
test.

## Tasks
- [x] T1 Core: `Threshold` per window through config, policy file
  (parse, render, log), the account choice, exhaustion, available-at,
  switch-back gap, quota notice and `status`; specs (`accounts.md`,
  `autopilot.md` "Notices", "Configuration", glossary) in the same commit
  — done when `weekly_threshold_forms_read`,
  `a_weekly_threshold_decides_the_seven_day_window`,
  `quota_weekly_warn_at_follows_quota_warn_at` pass; touches
  `claude-autopilot-core`
- [x] T2 Accounts screen and `--list`: the weekly threshold shown, `w` /
  `W` keys, README — done when `screen_sets_a_weekly_threshold` and the
  list test pass; touches `claude-autopilot-core`, `claude-autopilot`
- [x] T3 Close: `scripts/check --all`, specs index, state.

## Notes
- Resolution of an account's weekly threshold: its line's `weekly=`,
  then its `warn=`; the `default` line's `weekly=`, then its `warn=`;
  `QUOTA_WEEKLY_WARN_AT`, then `QUOTA_WARN_AT`. The 5-hour one: as
  before, ignoring every `weekly`.

## Outcome
`QUOTA_WEEKLY_WARN_AT`, `weekly=N` on account and `default` lines, `w` /
`W` on the accounts screen; each window judged against its own threshold
everywhere (D26). Gate: `scripts/check --all` green, 218 tests
(`.tmp/logs/check-all-20261211T055612Z.log`). Not released: waits on the
user.
