# B6 — A switch by another wrapper is noticed only when this one looks exhausted

Type: bug · Added 2026-12-23 · Closed 2026-12-23 (moved to M8, landed)

**Item.** A check that finds the account not exhausted runs no `cswap status`
(`planner/check.rs` `account_check`), so after another wrapper's switch
this one keeps the old account, with its threshold and rank. When the new
account is exhausted, the check then reads the change, takes the exhaustion
for the old account's and does not switch: one more compaction, or one
rate-limited `/compact`, before it does. Read from the code, not yet seen
live. Candidate: the record of B5, watched with inotify, fed to the planner
as a switch not its own.

**Resolution.** The switch record moves the account at once; tests `a_recorded_switch_moves_the_account_and_arms_the_dialog`, `two_sessions_compact_then_one_switch`. Commit: this commit.
