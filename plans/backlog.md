# Backlog

**Max item: B6**: the highest number ever assigned. A new item takes the
next number and updates this line in the same edit. Numbers are never reused.

Open questions, gaps, friction, bugs and ideas that are not milestone tasks.
Each states a candidate resolution ("investigate" alone is not one). Closing
an item moves it to `plans/archive/B<nnn>-<slug>.md`. Procedure: `backlog`
skill. Long-term ideas nobody is working towards go under "Parked" (same
numbering; moved back to Open when work starts).

## Open

### B2 · Does `autoContinueAtUsageLimit: false` take effect from `--settings`?

The wrapper sets it in its `--settings` file so that Claude Code does not
continue by itself at a usage limit (the wrapper handles limits). Claude
Code's settings reference scopes the key to user and managed settings, and
`/config` does not show it, so the M2 live probe could not see whether the
flag applies (D15). It matters once the wrapper acts on limits.
**Candidate resolution:** the first real usage limit under the wrapper
(D19: not forced in M4): its log shows `rate limit hit on account N`
when `StopFailure(rate_limit)` fires; watch whether Claude Code also
continues by itself after the reset.
If it does, the wrapper must treat Claude Code's own continue as a turn
(no double continue, I3), or the user sets the key in their user settings
(a decision for the user: the wrapper never edits them).

### B3 · Retype a command the session never received

A typed `/compact` or message with no reaction (no `PreCompact` in 60 s,
no `UserPromptSubmit` in 30 s) is dropped with a failure notice and never
retyped (D16). Overnight that can leave a session stopped until Claude's
next turn asks again, which may not come. **Candidate fix:** read the
session's transcript (`transcript_path`) after the deadline; if its last
user entry is older than the typing and does not hold the text, retype
once. Needs a probe of the transcript format first; retype only on a
positive "not received", never on a parse failure.
**Probe (2026-12-10, real transcripts):** a typed message is written
as a `type:"user"` entry when it is submitted, in order. A `/compact`
entry (`<command-name>/compact</command-name>`) carries its typing time
but is written only after compaction ends (after the
`isCompactSummary` entry; one took 76 s). So at the 60 s deadline a
`/compact` that arrived but whose `PreCompact` hook report was lost
looks the same as a lost one: the transcript proves "not received"
for messages only, never for `/compact`. The file also holds
undocumented entry types (`data-flow-records`, `api-request-blob`).
**Probe 2 (interactive and `-p`, a slow `UserPromptSubmit` hook):** the
prompt's entry is written only after the hook returns, so "absent" at
the deadline does not prove "not received" for messages either.
**Waits for** a real `got no reaction` in a wrapper log (D23); then a
better receipt to probe is the `idle_prompt` notification (fires only
once the prompt has sat idle, by when a received prompt is written).

### B5 — Another wrapper's switch can leave this session at the account-move dialog

Type: gap · Area: `specs/autopilot.md` "Limits" · Added 2026-12-23

The dialog is answered only after a switch this wrapper made
(`planner/check.rs` `arm_dialog`). `cswap` is per user, so with two wrapped
sessions a switch by one moves the other too; if that session's pair is not
in `approvedAccountMoves`, its next typed message waits behind the dialog,
gets no reaction in 30 s and the session stops. Read from the code, not yet
seen live. Candidate: record switches made by wrappers in the runtime
directory (from, to, time) and arm the dialog for one found there; the
user's own `cswap switch` stays theirs (I1).

### B6 — A switch by another wrapper is noticed only when this one looks exhausted

Type: bug · Area: `specs/autopilot.md` "Limits" · Added 2026-12-23

A check that finds the account not exhausted runs no `cswap status`
(`planner/check.rs` `account_check`), so after another wrapper's switch
this one keeps the old account, with its threshold and rank. When the new
account is exhausted, the check then reads the change, takes the exhaustion
for the old account's and does not switch: one more compaction, or one
rate-limited `/compact`, before it does. Read from the code, not yet seen
live. Candidate: the record of B5, watched with inotify, fed to the planner
as a switch not its own.

## Parked
