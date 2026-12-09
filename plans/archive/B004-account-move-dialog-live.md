# B4 — The wrapper answering the account-move dialog, live

Type: gap (evidence) · Added 2026-12-09 · Closed 2026-12-10 (answered)

**Item.** The wrapper's answer to Claude Code's account-move dialog (D20) is proven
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

**Resolution.** The M6 live switch-back run (`scripts/live-check
switch-back`, from account 2 up to rank 1, account 1: a pair not yet
approved) showed the dialog, and the wrapper answered it as
`specs/autopilot.md` specifies: "account-move dialog shown", three Downs,
Enter on "Continue, and don't ask again", Up, Enter on "Continue", then
"no longer answering (a message was submitted)"; Claude continued from
the handoff. Commit: this commit.
