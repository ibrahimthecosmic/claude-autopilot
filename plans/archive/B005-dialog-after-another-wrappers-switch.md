# B5 — Another wrapper's switch can leave this session at the account-move dialog

Type: gap · Added 2026-12-23 · Closed 2026-12-23 (moved to M8, landed)

**Item.** The dialog is answered only after a switch this wrapper made
(`planner/check.rs` `arm_dialog`). `cswap` is per user, so with two wrapped
sessions a switch by one moves the other too; if that session's pair is not
in `approvedAccountMoves`, its next typed message waits behind the dialog,
gets no reaction in 30 s and the session stops. Read from the code, not yet
seen live. Candidate: record switches made by wrappers in the runtime
directory (from, to, time) and arm the dialog for one found there; the
user's own `cswap switch` stays theirs (I1).

**Resolution.** The switch record arms the dialog in every wrapper (`specs/switching.md` "After another wrapper's switch"); test `a_recorded_switch_moves_the_account_and_arms_the_dialog`. Commit: this commit.
