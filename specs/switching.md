# Coordinated switch

Milestone: M8 · Code: `crates/claude-autopilot-core` (`planner`),
`crates/claude-autopilot` (the peer files)

## Overview

`cswap` is per user: a switch by one wrapper moves every session. A session
moved with a large context has all of it read again, uncached, on the new
account. So before a switch the wrappers **gather**: each session with a
large context is asked to write its handoff and compact, then one wrapper
switches, and all go on. There is no leader: each wrapper publishes its own
state in a file and acts on what the others publish.

## Goals and non-goals

- Goal: no session over `GATHER_CONTEXT` is moved uncompacted, unless it
  did not get ready within `GATHER_MAX`.
- Goal: every wrapper learns of a switch by another at once (account,
  threshold, account-move dialog).
- Goal: with no other wrapper running, behaviour is as before M8.
- Non-goal: an account per session (cswap has none; copied logins revoke
  each other on refresh).
- Non-goal: Claude Code sessions without a wrapper: they cannot be seen.

## Design

Constants: `GATHER_MAX` 10 min, `GATHER_CONTEXT` 100,000 tokens,
`GATHER_KEYS` 10 min, `CACHE_LIFE` 1 h, `GATHER_CHECK` 5 s.

### Peer files

In `<runtime dir>/peers/` (0700):

- `<pid>.lock`: `flock`ed by its wrapper for its whole life. A peer is
  **live** while the lock is held.
- `<pid>.json`: written to a temporary name and renamed, on change only:
  `{"v":1,"want":{"from":<slot>,"since":<boottime ms>}|null,
  "light":<bool>,"ready":[[<pid of a wanter>,<its since>]…]}`; at most 64 KiB, 64 entries.
- `switch.json`: the **switch record**, replaced under the switch lock:
  `{"v":1,"seq":N,"to":B,"email":<B's>|null,"by":<pid>,"times":[<boottime ms>…]}`,
  `times` holding the switches of the last hour.

`light`: the context is below `GATHER_CONTEXT`, or unknown because no turn
has run yet.

Each wrapper watches the directory with inotify. A wrapper removes its own
files at exit, and those of a dead peer when it finds the lock free. A
peers directory or watch that cannot be set up is logged, and the wrapper
switches alone, as before M8. At most 64 peers are read.

### Gathering

1. An account check that would switch because the account is exhausted or
   `off` publishes `want` and holds. With no other live peer it goes to
   step 4 at once.
2. A live peer on the same account answers a want by listing it in
   `ready` as soon as it is **ready**:
   - it is `light`; or
   - it compacted after the want's `since`; or
   - it is Idle or Waiting and its last turn ended over `CACHE_LIFE` ago
     (its cache is gone: compacting first saves nothing); or
   - it is a wanter itself; or
   - `request cancel` ran in it since the want.
3. A peer that is not ready is asked once while a want lasts:
   - Busy → a notice: `Autopilot: another session is about to switch the
     account for all sessions. Park the current step, write the handoff,
     then run claude-autopilot request compact --file <instructions>; you
     continue after the switch.`
   - Idle, with no user key for `GATHER_KEYS` → typed, under the typing
     rules: `Autopilot: another session is about to switch the account for
     all sessions. Start no new work: write the handoff, then run
     claude-autopilot request compact --then stop --file <instructions>.`
     With a due message, it asks for a plain `request compact` instead
     (`you continue after the switch`); with a wait armed, for `--then
     wait` with the same condition, since a new request cancels the wait.
   - Compacting, or a compact request pending → nothing.
4. When every live peer is ready, or `GATHER_MAX` after `since`, the
   wanter goes on with the account check (`specs/autopilot.md` "Limits"):
   lock, `cswap status`, `cswap list`, choice. The list is read after
   gathering, so it is fresh. A peer without a readable file is not ready.
5. After `cswap switch` the wanter writes the switch record, then releases
   the lock and clears its want. A check that ends without a switch
   clears the want too.

While any live peer wants a switch from this session's account, a ready
session types nothing but a pending `/compact`: due messages and wakes
stay due (a request drops a due message, as always), and the poweroff countdown does not run. Turns the user or a
background task starts are not stopped. It is released when no such want is
left. While gathering, a wrapper re-checks the locks every `GATHER_CHECK`
(a crash sends no event).

`request cancel` in the wanter ends its check. **No gathering**: a
`rate_limit` failure switches at once (`/compact` needs quota), also one
while gathering. A switch-back is not urgent: it happens only if every live
peer is `light` when it is due, asks nobody, and otherwise waits for the next
account check.

### After another wrapper's switch

A record with a new `seq`, `by` another pid: the account is `to` (logged),
snapshots count as after any switch, and the account-move dialog is armed
as for a switch of its own. An account check still gathering or waiting for
the lock ends. A foreign switch with no record is the user's: no dialog is
answered (I1). The bound of 6 switches an hour counts `times`.

### `--then stop`

`request compact --then stop`: after the compaction the account check runs
and nothing is typed. It takes no wait options.

## Decisions

- Files and `flock`, no leader and no messages between wrappers; rejected:
  a coordinator (its crash strands the others) (D29)
- Idle sessions are asked for a handoff; rejected: a bare `/compact` from
  the wrapper (Claude's own handoff loses less) (D29)

## Edge cases and failure modes

- A long tool call → `GATHER_MAX` passes, the switch goes ahead.
- Two wanters → each is ready for the other; the lock orders them; the
  second sees the record and does not switch.
- A wanter crashes → its lock is free, its want is void, peers are
  released; one that finds itself exhausted wants in its turn.
- A session started while gathering → no turn yet: ready.
- No account has quota → the check becomes a limit wait and clears the
  want; each peer meets the limit at its own check, already compacted.
- Claude ignores the request → not ready, until `GATHER_MAX`.
- The user is typing in an idle session → not asked, until `GATHER_MAX`.
- A record or peer file that does not read → logged; the peer is not ready.

## Interactions

- `specs/autopilot.md` "Limits", "Typing", "Notices": extended as above.
- `specs/accounts.md` "The account choice": unchanged; the switch-back
  adds the condition above.
- `CLOCK_BOOTTIME` is the same for every process, so `since` compares.
- Prompt caches do not carry across accounts, and last 1 h: unverified;
  the design only loses quota, never correctness, if wrong.

## Acceptance

Core tests in `claude-autopilot-core` `it::gather`:
- `alone_switches_at_once`, `waits_for_every_peer_then_switches`,
  `gives_up_waiting_after_ten_minutes`, `a_dead_peer_is_not_waited_for`
- `a_busy_peer_gets_a_notice_once`, `an_idle_peer_is_asked_to_hand_off`,
  `recent_keys_keep_an_idle_peer_unasked`, `a_cold_peer_is_ready`
- `a_ready_peer_types_nothing_until_released`,
  `then_stop_types_nothing_after_the_compaction` (in `it::compaction`),
  `a_due_message_or_a_wait_survives_the_gathering`
- `a_rate_limit_does_not_gather`, `a_switch_back_asks_nobody`,
  `cancel_leaves_the_gathering`
- `a_recorded_switch_moves_the_account_and_arms_the_dialog`,
  `the_switch_bound_is_shared`

End to end in `claude-autopilot` `it::gather`, two wrappers, a fake claude
and a fake cswap: `two_sessions_compact_then_one_switch`.
