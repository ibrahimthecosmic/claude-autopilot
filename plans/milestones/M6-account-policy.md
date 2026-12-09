# M6 — Account policy

Status: Done 2026-12-10 · Branch: `m6-account-policy` (merged) · Opened 2026-12-10

## Goal
Account policy: excluded and ranked accounts, thresholds per account,
switch-back, the accounts screen (`specs/accounts.md`, D25).

## Exit gate
`scripts/check --all` green with every `specs/accounts.md` Acceptance
test; probe: inotify events for a rename and an in-place write recorded
in the spec; live (with the user's go-ahead): `scripts/live-check
switch-back` returns to rank 1 after a compaction.

## Tasks
- [x] T1 Probe inotify on a watched directory: events for a rename into
  it, an in-place write, a delete, and the directory created after the
  watch — done when `specs/accounts.md` "Interactions" names the probe
  and its result; touches specs only (probe in `.tmp/`)
- [x] T2 `policy` module in the core: parse the policy file, reject
  invalid files whole, resolve an account's threshold — done when
  `valid_forms_read`, `each_invalid_form_rejects_the_file` pass;
  touches `claude-autopilot-core`
- [x] T3 The account choice with a policy: eligible (off, no email),
  order (ranked, then quota), the limit wait over non-`off` accounts,
  switch-back candidates with `SWITCH_BACK_GAP`, known available-at —
  done when `no_policy_chooses_as_before`,
  `an_off_account_is_never_chosen`, `ranked_before_quota_in_rank_order`
  pass; touches `claude-autopilot-core` (`cswap`)
- [x] T4 The planner: a policy event (in force, rejected → last good,
  broken at start), the current account's email from `cswap status`,
  per-account thresholds in exhaustion and the quota notice (re-evaluated
  on a policy change), the account check's off-current and switch-back
  branches; `specs/autopilot.md` "Limits" and "Notices" and the glossary
  changed in the same commit — done when
  `an_accounts_threshold_replaces_quota_warn_at`,
  `switch_back_after_compaction_when_the_higher_account_reset`,
  `no_list_while_the_higher_account_has_not_reset`,
  `no_switch_back_inside_the_gap`,
  `an_off_current_account_is_left_at_the_check`,
  `a_rejected_file_keeps_the_last_good_policy`,
  `a_broken_policy_at_start_never_switches` pass; touches
  `claude-autopilot-core` (`planner`)
- [x] T5 The wrapper: read the policy file at start, watch it with
  inotify, feed the planner; `status` shows the policy;
  `specs/autopilot.md` "Configuration" and "Interactions" changed — done
  when `it::accounts` `a_saved_policy_is_applied_by_a_running_wrapper`
  passes; touches `claude-autopilot`
- [x] T6 `accounts` as a first argument never starts a session;
  `accounts --list` — done when `list_prints_the_policy`,
  `list_exits_1_on_an_invalid_file` pass and "Real binary and
  pass-through" names `accounts`; touches both crates (`launch`)
- [x] T7 The accounts screen: rows, keys, threshold entry, atomic save,
  change-on-disk check, terminal restore, too-small terminal; README
  usage — done when `screen_edits_and_saves`,
  `screen_restores_the_terminal` pass; touches `claude-autopilot`
- [x] T8 `scripts/live-check switch-back`: a ranked policy,
  a forced compaction, the check returns to rank 1 — done when the mode
  runs against fakes in a dry run; the real run waits for the user's
  go-ahead (it moves every session)

## Notes
- `specs/autopilot.md` is Implemented: each of its changed sections lands
  with the code that implements it (list at the end of
  `specs/accounts.md` "Design").
- The policy reaches the planner as an event; the core never reads the
  file (pure core).

## Outcome

Landed: the policy file (`ranked`, `quota`, `off`, thresholds per account
and a default; a rejected file keeps the last valid policy), read at start
and watched with inotify; the account choice by mode, rank and threshold;
switch-back up the ranks at an account check, with `SWITCH_BACK_GAP` and
known available-at; the current account's email from `cswap status`;
`status` reports the policy; `claude-autopilot accounts` (a full-screen
editor, no new dependency) and `accounts --list`.

Gate: `scripts/check --all` green, 212 tests, deny ok
(`.tmp/logs/check-all-20261209T194508Z.log`); `scripts/live-check
switch-back` PASSED (`.tmp/logs/live-switch-back-20261209T194740Z.log`):
from rank 2 to rank 1 after a compaction, the account-move dialog
answered as specified, which also closed B4. No follow-up backlog items.
