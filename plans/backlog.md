# Backlog

**Max item: B4**: the highest number ever assigned. A new item takes the
next number and updates this line in the same edit. Numbers are never reused.

Open questions, gaps, friction, bugs and ideas that are not milestone tasks.
Each states a candidate resolution ("investigate" alone is not one). Closing
an item moves it to `plans/archive/B<nnn>-<slug>.md`. Procedure: `backlog`
skill. Long-term ideas nobody is working towards go under "Parked" (same
numbering; moved back to Open when work starts).

## Open

### B1 · Ctrl-Z does not suspend a wrapped session

Under the wrapper the session leads its own session; its parent (the
wrapper) is in another, so Linux treats its process group as orphaned and
ignores SIGTSTP (only SIGSTOP stops it), the same as under tmux. Plain
`claude` suspends on Ctrl-Z, so this is a gap in I1.
**Candidate fix:** a session-leader helper: the wrapper starts
`claude-autopilot __leader` on the pty (setsid, TIOCSCTTY, the existing
`pre_exec`); the helper spawns claude with `process_group(0)` and gives it
the foreground (`tcsetpgrp`), so claude's group has a parent in its session.
On claude stopping, the helper stops itself with SIGSTOP; the wrapper sees
it stopped, restores the terminal and stops itself; on SIGCONT the chain
reverses. Cost: one extra small process per session. Test:
`passthrough::ctrl_z_leaves_the_session_running` becomes a suspend/resume test.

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

### B4 · The wrapper answering the account-move dialog, live

The wrapper's answer to Claude Code's account-move dialog (D20) is proven
end to end with the fake claude, and live only by the T7a probe pressing
the same keys: by the M4 live run, pair 4 → 1 was approved, so no dialog
showed. **Candidate resolution:** at M5's live check, a `live-check
switch` run to an unapproved pair (the user approves the target account
first: a switch moves all their sessions), expecting the log lines
"account-move dialog shown" … "Enter on \"Continue\"" and the held message
submitted. *M5 (2026-12-10):* the user approved the pair 2 ↔ 4, but the
wrapper chooses the available account with the lowest window, and with
1 at 0%/19%, 2 at 85%/45% and 4 (active) at 68%/84% no `QUOTA_WARN_AT`
makes it pick 2 from 4. Run it when 4's highest window is above 2's
(`live-check --warn-at N switch` with N between them), or from 2 once 2's
is above 4's.

## Parked
