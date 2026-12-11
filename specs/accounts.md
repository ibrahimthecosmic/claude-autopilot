# Accounts

Milestone: M6 · Code: `crates/claude-autopilot-core` (`policy`, the
account choice in `cswap`, `planner::limits`, `planner::check`),
`crates/claude-autopilot` (the policy file watch, the accounts screen)

## Overview

The **account policy** says which accounts the wrapper may use, in what
order, and at what usage each one counts as exhausted. Without one, the
wrapper treats every account alike: any account can be switched to, the
one with the most quota left wins, and `QUOTA_WARN_AT` applies to all
(`specs/autopilot.md` "Limits"). With one, a person can keep an account
off limits (a work login), make one account the first choice and have the
wrapper come back to it after it resets, and drain a spare account
further than the main one. The policy lives in its own file, written by
the **accounts screen** (`claude-autopilot accounts`), a small full-screen
editor, or by hand; running wrappers pick up a change when the file
changes.

## Goals and non-goals

- Goal: an excluded account is never switched to by the wrapper.
- Goal: ranked accounts are used in rank order; after a compaction the
  wrapper typed, it moves back up to a higher-ranked account that has
  reset.
- Goal: a threshold per account, with a default for all; the weekly
  (7-day) window's settable apart from the 5-hour one (D26).
- Goal: no policy file → behaviour exactly as before M6.
- Goal: the screen needs no new dependency and no running wrapper.
- Non-goal: switching back at any time other than an account check
  (mid-task, or on a timer when the higher account resets). A switch
  needs a compaction first (D4); the wrapper does not compact to switch.
- Non-goal: a policy per project or per session: one per user, as cswap
  is.
- Non-goal: editing cswap's accounts (adding, removing, logging in):
  that is cswap's job.

## Design

### The policy file

`$XDG_CONFIG_HOME/claude-autopilot/accounts` (`XDG_CONFIG_HOME` unset or
empty: `~/.config`). Text, UTF-8, at most 64 KiB and 64 account lines.
One entry per line; blank lines and lines starting with `#` are ignored;
words are separated by spaces or tabs.

```
# claude-autopilot account policy: edit with `claude-autopilot accounts`
default warn=90 weekly=85
alice@example.com ranked
bob@example.com ranked warn=98
carol@example.com quota weekly=95
work@example.com off
```

- `default [warn=N] [weekly=N]` (at least one): the threshold of every
  account without its own; at most one such line.
- `<email> <mode> [warn=N] [weekly=N]`: one account. **Modes**:
  - `ranked`: used in the order of the `ranked` lines in the file (the
    first one is rank 1, the top).
  - `quota`: unranked; picked by quota left, as before M6.
  - `off`: **excluded**: never switched to.
- `N` is a whole number 1–100, as `QUOTA_WARN_AT` reads. `warn=` and
  `weekly=` come in either order, each at most once per line.
- Emails match `cswap list`'s `email` and `cswap status`'s `email`
  ignoring ASCII case. An account cswap has that no line names is `quota`
  with the default threshold. A line whose email cswap does not have is
  kept and ignored.
- **The threshold** of an account is one per window, from the most
  specific level to the least: its line, the `default` line, then the
  configuration (`specs/autopilot.md` "Configuration").
  - 5-hour: its `warn=`, else the `default` line's `warn=`, else
    `QUOTA_WARN_AT`.
  - 7-day: its `weekly=`, else its `warn=`; else the `default` line's
    `weekly=`, else its `warn=`; else `QUOTA_WEEKLY_WARN_AT`, else
    `QUOTA_WARN_AT`. So `warn=` alone covers both windows, as before
    `weekly=` existed (D26).

  It replaces `QUOTA_WARN_AT` everywhere `specs/autopilot.md` "Limits"
  and "Notices" use it for that account, each window against its own:
  whether it is exhausted or available, its available-at (the latest
  reset among the windows at or past theirs), the switch-back gap, and
  its quota notice (whose `<W>` is that window's threshold).
- **Invalid** file: a line that is not one of the forms above, an email
  named twice, a second `default` line, `warn=` or `weekly=` twice on a
  line, a value out of range, the size or
  line bound passed, or text that is not UTF-8. The whole file is
  rejected, never a part of it: dropping an `off` line would make that
  account usable (I5).

### Reading it in the wrapper

- Read at start, and again whenever it changes: the wrapper watches the
  directory with inotify (`IN_CLOSE_WRITE`, `IN_MOVED_TO`, `IN_DELETE`,
  `IN_MOVED_FROM` for that name; no polling, I6). A directory that does
  not exist yet is watched from its nearest existing parent (`IN_CREATE`,
  `IN_MOVED_TO`) and re-armed when it appears; a watched directory that
  is removed (`IN_DELETE_SELF`, then `IN_IGNORED`: the watch is gone)
  counts as the file deleted and is watched from its parent again. A watch that cannot be set (inotify limit) is logged;
  the policy read at start then stays until the wrapper exits.
- Every read is logged with its outcome: the policy as read (modes,
  ranks, thresholds), "no policy file", or the reason it was rejected.
- The policy in force:
  - valid file → it;
  - no file, or the file deleted → **no policy** (behaviour before M6);
  - invalid or unreadable file → the **last good policy** this wrapper
    read stays in force, and a failure notice says the file was rejected
    and why (once per distinct reason). With no last good policy (at
    start, or after no file), the policy is **broken**: the account check never switches
    and never waits (`Nothing`, with a failure notice), until a valid
    file or no file is read. The quota notice still uses `QUOTA_WARN_AT`.
- The wrapper reads and parses; the planner gets the result as an
  event (policy in force, or rejected with the reason) and stays pure.
- A change takes effect from the next snapshot (thresholds: the quota
  notice and exhaustion are re-evaluated against the latest counted
  snapshot at once, so lowering a threshold can raise the notice
  immediately) and the next account check (modes and ranks). It never
  interrupts a running check: a check uses the policy in force when it
  read `cswap list`.

### The current account's email

The policy names emails; the planner tracks slots. The current account's
email comes from `cswap status --json --offline` (`email`) at start and at
every account check, and from `cswap list` for an account the wrapper
switched to. Unknown (status failed, no email) → the current account
counts as `quota` with the default threshold, and switch-back is not
considered (it needs the current rank).

### The account choice

Replaces the choice in `specs/autopilot.md` "Limits" ("Account check").
An account is **eligible** when it is not the current one, its mode is
not `off`, `usageStatus` is `ok`, and every window is below its threshold.
With a policy in force, an account `cswap list` gives no email for is
never eligible: it cannot be told apart from an `off` one.
**Order** of eligible accounts: `ranked` ones by rank, then `quota` ones
by the lowest maximum window percentage (ties: lowest slot).

At an account check, after reading the current account and the policy:

1. **Current exhausted** (as before, with its threshold) **or current
   `off`**: `cswap list`; switch to the first eligible account in the
   order. None eligible:
   - exhausted → the limit wait of `specs/autopilot.md` "Limits", over the
     accounts not `off` (the current one counts if it is not `off`; an
     `off` current account's available-at is not considered, so the wait
     switches away from it);
   - only `off` (not exhausted) → stay, log ("the current account is off
     limits, no other account is available"), and a failure notice once
     per account check. The session keeps working.
2. **Current not exhausted, ranked at rank r, or `quota` while any
   account is ranked:** a **switch-back** is due if some ranked account
   above it (rank < r; every ranked account for a `quota` current) might
   be eligible: its **known available-at** has passed, or it has none.
   Due → `cswap list`; switch to the first eligible account that is
   ranked above the current one and whose every window is at least
   `SWITCH_BACK_GAP` (10 points, fixed) below its threshold for that
   window; none → stay.
   The gap stops a switch to an account that the next snapshot would
   make exhausted again (each such round trip costs a compaction). Not due → no `cswap list`,
   nothing (I4).
3. Otherwise → nothing.

- **Known available-at** of an account: from the last `cswap list` this
  wrapper read, the account's available-at at its threshold then (none:
  it was eligible, or a window it is past had no reset); for the account
  the wrapper just switched away from, its latest counted snapshot's.
  Kept per email in memory, for at most 64 accounts; it ends with the
  wrapper.
- An account that is eligible in a list but not switched to (a better one
  was) has no known available-at, so the next check lists again. One
  `cswap list` per account check, never more (I4).
- A switch-back is an ordinary switch: logged first (I3), under the lock,
  counted in the 6-switches-an-hour bound, followed by the account-move
  dialog and the counted-snapshot rule of `specs/autopilot.md` "Limits".
  It is not a limit cycle (the account was not exhausted).
- Then **continue** as after any account check.

### The accounts screen

`claude-autopilot accounts [--list]`. A first argument `accounts` never
starts a session, like the client subcommands (`specs/autopilot.md`
"Real binary and pass-through"; with the alias, `claude accounts`;
`\claude accounts` gives a session with that prompt).

- Runs `cswap list --json` once at open and on `r` (the person chose to
  look at accounts; not a wrapper decision, so I4 does not count it), and
  reads the policy file. A cswap failure → the screen opens with the
  policy file's accounts only, the usage columns empty, and the error on
  the status row.
- **`--list`**: no screen; prints one line per account (rank or mode,
  slot, email, 5-hour and 7-day percent and reset, threshold as the
  screen's column, active)
  and, last, the policy file's state (path, valid / rejected and why /
  none). Exit 0; 1 when cswap failed or the file is invalid. For Claude
  and scripts; needs no terminal.
- Without `--list`, stdin and stdout must be terminals; otherwise usage
  on stderr, exit 2.
- **Rows**, in policy order: ranked (numbered 1…), then `quota`, then
  `off`, then lines whose email cswap does not have (dimmed, "not in
  cswap"). Columns: rank/mode, slot, email (cut with `…` to fit), 5-hour
  and 7-day percent with reset (local time), threshold (`90` for its own,
  `90*` for the default; `80/95` when the 7-day one differs from the
  5-hour one), `●` on the active account. A header row with the default
  threshold (`, weekly N%` when it differs) and its source (`policy
  file`, the configuration keys set and where, or `built-in`); a status
  row; a key row.
- **Keys** (raw mode, keys as Claude Code's terminal would send them):
  | Key | Action |
  | --- | ------ |
  | ↑ ↓, `k` `j` | select |
  | Shift-↑ Shift-↓, `K` `J` | move the selected ranked row up or down in rank |
  | `p` | `quota` → `ranked` (last rank); `ranked` → `quota` |
  | `x` | → `off`; `off` → `quota` |
  | `t` | the selected account's threshold: digits, Enter sets, empty Enter clears (default), Esc cancels |
  | `T` | the default threshold, as `t`; empty clears the `default` line's `warn=` |
  | `w` | the selected account's weekly threshold (`weekly=`), as `t` |
  | `W` | the default weekly threshold, as `T` |
  | `d` | delete a "not in cswap" row |
  | `r` | refresh from cswap |
  | `s` | save |
  | `q`, Esc | quit; with unsaved changes the status row asks `s` save, `q` discard, any other key back |
  | Ctrl-C | quit without saving |
- **Save**: writes the whole file (header comment, `default` line if
  set, then one line per row in screen order, unknown rows kept) to a
  temporary file in the same directory (mode 0600, `fsync`), then
  `rename` over the old one, so a wrapper never reads half a file; the
  directory is created (0700) if missing. Hand comments are not kept
  (the header says so). A failure → the error on the status row, nothing
  replaced. Saving the file with no account eligible at all (every
  account `off`) is allowed, with a warning on the status row.
- If the file changed on disk since it was read (mtime and size), save
  asks first (`s` overwrite, any other key back).
- The terminal is restored on every exit path (quit, Ctrl-C, panic,
  SIGTERM, SIGHUP): the alternate screen left, the cursor shown, the
  modes back. Resize redraws. Below 50 columns or 8 rows the screen
  shows only "terminal too small" until it is resized.
- No timers and no background work: it redraws on a key, a resize or a
  finished `cswap list`.

*Built:* `cswap list` runs in the foreground, with "reading cswap list…"
on the screen; keys typed meanwhile are read after it. Esc quits like
`q`. SIGTERM and SIGHUP end the screen with status 128 + the signal, the
terminal restored. `p` on an `off` row is refused with a hint (`x`
first). On save, a `quota` account with no threshold of its own gets no
line unless the file already had one (an account no line names is
`quota`), so saving without edits does not list every account.

### `status`

`status` and `status --json` add the policy in force (none, valid, last
good with the rejection reason, broken: `policy.state`,
`policy.rejected`) and the current account's email, mode, rank and
thresholds (`policy.current`: `threshold` the 5-hour one,
`weekly_threshold` the 7-day one; the text form adds `, weekly N%` when
they differ). When the file was read is in the log, one
line per read.

### Changes to `specs/autopilot.md` on implementation

Made in the commit that implements them:
- "Limits", "Account check": the choice and "Not exhausted → nothing"
  point here (done, M6 T4).
- "Notices", quota: `QUOTA_WARN_AT` → the account's threshold (done, M6
  T4).
- "Real binary and pass-through": `accounts` beside the client
  subcommands (done, M6 T6).
- "Configuration": `QUOTA_WARN_AT` is the base default, overridden per
  account here; the policy file named (done, M6 T5);
  `QUOTA_WEEKLY_WARN_AT` (done, M7 T1).
- "Interactions", cswap: `cswap status --json` `email` (probed with cswap
  0.3.2) (done, M6 T5).
- Glossary (`specs/README.md`): exhausted / available use the account's
  threshold; new terms below (done, M6 T4).

New glossary terms: **account policy** (the modes, ranks and thresholds
in force), **policy file**, **mode** (`ranked`, `quota`, `off`),
**rank**, **excluded** (mode `off`), **threshold** (of an account),
**eligible**, **switch-back**, **known available-at**, **accounts
screen**.

## Decisions

- The policy in its own file, written whole by the screen; rejected: keys
  in `~/.config/claude-autopilot/config` (the screen would have to edit a
  hand-written file and keep its comments; an email does not fit in a
  key name) (D25)
- An invalid file is rejected whole, the last good policy kept, and none
  at start means no switching; rejected: skipping bad lines (a dropped
  `off` makes a forbidden account usable) (D25)
- Picked up through inotify; rejected: read once at start (a change made
  for an overnight run would need a restart), read at each check (a
  lowered threshold would not raise the notice that leads to the check)
  (D25)
- Switch-back only at an account check, `cswap list` only when a higher
  account may have reset; rejected: a timer at the higher account's reset
  (a switch needs a compaction first, D4) (D25)
- Accounts by email; rejected: slot numbers (they change when cswap's
  accounts change) (D25)
- A weekly threshold beside `warn=`, which keeps covering both windows;
  rejected: `warn=` for the 5-hour window only (existing files would
  change meaning silently) (D26)
- The screen drawn with the terminal code the wrapper has; rejected: a
  TUI crate (a heavy dependency for one screen of rows) (D25)

## Edge cases and failure modes

- Every account `off` → the check never switches; an exhausted current
  account → the limit wait over no accounts: `Nothing`, failure notice.
- The current account is `off` and exhausted, every other account
  exhausted → the limit wait switches to the non-`off` account with the
  earliest available-at.
- The rank-1 account resets while the session works on rank 2 → nothing
  until the next compaction the wrapper types; then the check lists and
  switches back.
- A ranked account above the current one keeps failing `usageStatus` →
  never eligible, never a known available-at: one `cswap list` at each
  account check, no more (I4).
- The policy file is replaced while a check runs → that check finishes
  with the policy it started with; the next uses the new one.
- Two wrappers → both watch the same file; each switches back on its own
  check, serialized by the switch lock; the second sees the first's
  switch as a foreign one (`specs/autopilot.md` "Limits").
- Two screens open at once → the second to save sees the file changed and
  asks before overwriting.
- A ranked account at 85% with a threshold of 90 → not switched back
  to (inside `SWITCH_BACK_GAP`); after its reset (near 0%) it is.
- cswap lists an account without an email while a policy is in force →
  never eligible, logged.
- An email in the file that differs only in case from cswap's → matched.
- The user's own `cswap switch` to an `off` account → noticed at the next
  account check (a foreign switch); the check then moves off it.
- Policy file is a symlink → followed for reading; the screen's save
  replaces the link with a file (logged on the status row).

## Interactions

- `specs/autopilot.md` "Limits": the account check, the limit wait, the
  bounds, the lock, the account-move dialog and counted snapshots are
  used as they are; this spec replaces only the choice and adds the
  switch-back.
- `specs/autopilot.md` "Notices": the quota notice, with the account's
  threshold.
- `specs/autopilot.md` "Configuration": `QUOTA_WARN_AT`,
  `QUOTA_WEEKLY_WARN_AT`, `CSWAP`.
- cswap 0.3.2: `cswap status --json --offline` has `email` beside
  `activeAccountNumber` (probed 2026-12-10); `cswap list --json`
  `accounts[].email` (probed in M4).
- Linux inotify on the directory (probed 2026-12-10, kernel 7.0, rustix
  1.1, `.tmp/probe-inotify`): a temporary file written then renamed over
  the name gives `IN_CREATE`, `IN_CLOSE_WRITE`, `IN_MOVED_FROM` for the
  temporary name and `IN_MOVED_TO` for the name; an in-place write gives
  `IN_CLOSE_WRITE`; a delete `IN_DELETE`; removing the directory
  `IN_DELETE_SELF` then `IN_IGNORED`; a watch on the parent sees the
  directory created (`IN_CREATE | IN_ISDIR`). Events name the entry, so
  the temporary file's own events are told apart by name.

## Acceptance

- No policy file → the choice and every test of `specs/autopilot.md`
  "Limits" unchanged — test `claude-autopilot-core` `cswap`
  `no_policy_chooses_as_before`
- The policy file parses; every invalid form is rejected whole — test
  `claude-autopilot-core` `policy` `valid_forms_read`,
  `each_invalid_form_rejects_the_file`
- An `off` account is never chosen, by a switch or a limit wait — test
  `claude-autopilot-core` `cswap` `an_off_account_is_never_chosen`
- Ranked accounts win in rank order over quota left — test
  `claude-autopilot-core` `cswap` `ranked_before_quota_in_rank_order`
- A per-account threshold decides exhaustion, eligibility, available-at
  and the notice — test `claude-autopilot-core` `planner`
  `an_accounts_threshold_replaces_quota_warn_at`
- `weekly=` and `QUOTA_WEEKLY_WARN_AT` set the 7-day window's threshold
  apart; unset, it follows `warn=` / `QUOTA_WARN_AT`; each window is
  judged against its own for exhaustion, eligibility, available-at, the
  switch-back gap and the notice — tests `claude-autopilot-core`
  `policy` `weekly_threshold_forms_read`, `config`
  `quota_weekly_warn_at_follows_quota_warn_at`, `accounts`
  `a_weekly_threshold_decides_the_seven_day_window`
- After a compaction, a higher-ranked account that reset is switched back
  to; one not yet reset causes no `cswap list` — test
  `claude-autopilot-core` `planner`
  `switch_back_after_compaction_when_the_higher_account_reset`,
  `no_list_while_the_higher_account_has_not_reset`,
  `no_switch_back_inside_the_gap`
- The current account `off` → moved off at the check; none eligible →
  stays with a failure notice — test `claude-autopilot-core` `planner`
  `an_off_current_account_is_left_at_the_check`
- An invalid file keeps the last good policy; at start, no switching —
  test `claude-autopilot-core` `planner`
  `a_rejected_file_keeps_the_last_good_policy`,
  `a_broken_policy_at_start_never_switches`
- A saved file reaches a running wrapper without a restart — test
  `claude-autopilot` `it::accounts`
  `a_saved_policy_is_applied_by_a_running_wrapper`
- `accounts --list` prints the merged view; exits 1 on an invalid file —
  test `claude-autopilot` `it::accounts` `list_prints_the_policy`,
  `list_exits_1_on_an_invalid_file`
- The screen and `--list` show and set the weekly threshold — test
  `claude-autopilot` `it::accounts` `screen_sets_a_weekly_threshold`,
  `list_shows_weekly_thresholds`
- The screen reorders, excludes, sets thresholds and saves atomically;
  the terminal is restored on quit and Ctrl-C — test
  `claude-autopilot` `it::accounts` `screen_edits_and_saves`,
  `screen_restores_the_terminal`
- With a ranked order set, a live run switches back to rank 1 after its
  reset — `scripts/live-check switch-back` (moves every session: ask
  first; `--dry-run` prints the plan only)
