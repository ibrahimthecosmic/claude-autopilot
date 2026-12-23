# Decisions

**Max: D29**. Newest first. Grep, never read whole:
`grep -n '^## D' plans/decisions.md` lists them, `grep -n -A6 '^## D12 '`
shows one. Entry format (`backlog` skill "Decisions"):

```markdown
## D<n> · YYYY-MM-DD · <title>

**Decision.** <what was chosen>. **Why.** <the reason that would still
convince someone in a year>. **Rejected.** <alternatives and why not>.
**Source.** <user's words with the date, a backlog item, a spec section>.
```

## D29 · 2026-12-23 · Sessions gather before an account switch

**Decision.** Before a switch every wrapped session with a large context
is asked for a handoff and a compaction, for at most 10 min; then one
wrapper switches. State is shared through files, with no leader. **Why.** A
switch moves every session, and a moved context is read again in full: about
1% of a 5-hour window for 70k tokens in the logs, against 0.3% for a
compaction (141 of them, median 38 s). **Rejected.** A coordinator process or
leader (its crash strands the rest); an account per session (cswap has
none, and copied logins revoke each other); a bare `/compact` typed into
idle sessions. **Source.** User, 2026-12-23: "once all sessions settled,
then switch the account and tell all sessions to continue"; "can't we ask
it to request /compact after writing handoff instead of directly running
/compact? Everything else is fine."

## D28 · 2026-12-23 · No typed message outlives a turn that can take it

**Decision.** D27 (3) covered the continue message only; it now holds for
every message the wrapper types (wake, retry): a turn that starts first, or
the next tool call of a turn already running, gets it as context. A new
compact request and `request cancel` also drop one that is already due.
**Why.** Wrapper log of 2026-12-23: a `--then wait` pid exited at 08:03 in
the middle of a turn; Claude asked for a new compaction at 08:08:13, which
cancelled only an armed wait, so `pid N exited. Read <handoff> and
continue.` was typed at 08:08:21, just before that `/compact`.
**Rejected.** Dropping a wake that fires during a turn (a turn about
something else may end without going back to the task; a missed wake costs
the night): with no tool call left in the turn it is still typed.
**Source.** User, 2026-12-23: "The continution message bug appeared again."

## D27 · 2026-12-22 · Cancelled compactions, bare /compact, a turn before the continue

**Decision.** (1) A `UserPromptSubmit` while Compacting, after
`PreCompact`, means the compaction was cancelled: the request is dropped
with a notice and a new one is accepted. (2) A bare `/compact` carries out
the request whoever typed it. (3) A turn that starts before the continue
message is typed gets it as hook context instead. **Why.** Wrapper logs of
2026-12-21 and 22: a cancelled `/compact` sends no hook event, so requests
were refused until the 10 min cap; a background task that finished during
the compaction started a turn of its own, and the continue message was
typed when that turn ended, 22 and 36 min later. A bare `/compact` from
the user got no instructions, and the wrapper then compacted again.
Of 106 logged compactions, the 103 that ended had no prompt inside and the
3 that had one never ended. **Rejected.** The interrupt key as the sign
of a cancel (it may only clear a draft); a tool event as the sign (two
completed compactions had them); dropping the continue message when a turn starts (a short
notification turn would leave the session stopped overnight).
**Source.** User, 2026-12-22: "/compact happens without instruction, also
sometimes it sends 'Autopilot: ...' message at the middle of the session
[…] If /compact is cancelled with CTRL+C, asking for /compact again
doesn't work".

## D26 · 2026-12-11 · A weekly threshold apart from the 5-hour one

**Decision.** The 7-day window gets its own threshold: `QUOTA_WEEKLY_WARN_AT`
in the configuration and `weekly=N` on the policy file's account and
`default` lines (and on the accounts screen). `warn=` / `QUOTA_WARN_AT`
stay the threshold of both windows; `weekly` overrides the 7-day one only.
Resolution goes from the most specific level to the least (the account's
line, the `default` line, the configuration), and within a level `weekly`
before `warn`. **Why.** The 5-hour window resets within hours, so running
it close to 100% costs little; the weekly one resets once a week, and a
person may want to stop earlier (or drain a spare account further) there.
Keeping `warn=` for both leaves every existing file and config unchanged.
**Rejected.** `warn=` meaning the 5-hour window only (an existing setup's
weekly threshold would change silently); config only (no per-account
weekly threshold); `default weekly=` before an account's own `warn=` (an
account's own line is the most specific statement about it).
**Source.** User, 2026-12-11: "We need a way to set threshold for weekly
separately"; chose config + policy, `warn` covering both.

## D25 · 2026-12-10 · An account policy file: ranks, exclusions, thresholds per account

**Decision.** A per-user file, `~/.config/claude-autopilot/accounts`,
names accounts by email with a mode (`ranked` in file order, `quota`, or
`off`) and an optional threshold; a `default` line overrides
`QUOTA_WARN_AT`. Running wrappers watch it with inotify. An invalid file
is rejected whole: the last good policy stays, and with none at start the
account check never switches. Ranked accounts come before quota-picked
ones; after a compaction the wrapper typed, it switches back to a
higher-ranked account that is at least 10 points under its threshold,
running `cswap list` only when such an account's known available-at has
passed. `claude-autopilot accounts` edits the file on a full-screen list
drawn with the terminal code the wrapper already has. Spec:
`specs/accounts.md`. **Why.** An excluded account must never be used,
so a partly read file must not be applied: a dropped `off` line would
make it usable. A file of its own can be written whole and atomically by
the screen, with no hand-written config to merge. Slots change when
cswap's accounts change; emails do not. inotify makes a change take
effect overnight without a restart, and costs nothing while idle (I6).
The switch-back waits for a compaction because switching mid-task costs
the prompt cache (D4); the 10-point gap stops the wrapper switching to
an account the next snapshot would exhaust again, a round trip that
costs a compaction. **Rejected.** Keys in the main config (an email
cannot be a key name, and the screen would have to keep a hand-written
file's comments); slot numbers; reading the file only at start (a
restart for each change) or only at account checks (a lowered threshold
would not raise the notice that leads to a check); a timer at the higher
account's reset (a switch needs a compaction first); one global
threshold only (the user chose one per account); a TUI crate (a heavy
dependency for one list). **Source.** User, 2026-12-10: "a way to
off-limit accounts, also make an account top-priority … as soon as
(1)'s limit reset we come back to it (ofcourse after compaction) … the
threshold to be customizable … TUI"; then chose a full ordered list,
thresholds per account with a global default, the built-in screen with
no dependency, and accounts by email.

## D24 · 2026-12-10 · A session leader on the pty for Ctrl-Z; raw mode entered with a drain

**Decision.** The wrapper starts this binary as `claude-autopilot-leader`
on the pty, and the leader runs claude in a foreground process group of
its own (B1). Raw mode is entered with `TCSADRAIN`, left with
`TCSAFLUSH`. **Why.** Claude Code suspends by raising SIGTSTP on itself,
which Linux discards for an orphaned group, and claude's group is
orphaned whenever its parent is in another session: only a parent inside
the pty's session fixes that, and the wrapper cannot be in two sessions.
The leader is a mode of the same binary (no second artefact to install)
selected by `argv[0]` (an argument would collide with a prompt), and it
needs no new `unsafe`: `process_group(0)` and `tcsetpgrp` from the group
that holds the terminal are safe calls. It costs 144 kB private memory
and no idle CPU. A flush on entry dropped keys typed just after `fg`.
**Rejected.** Catching 0x1a in the wrapper (Claude Code decides what
Ctrl-Z means in raw mode, and the stop would still be discarded); a
hidden subcommand (`claude __leader` would no longer be a prompt);
setting the foreground from claude's side in `pre_exec` (a second
`unsafe` block). **Source.** B1; D23 (B1 next); user, 2026-12-10: "make
the decisions for me".

## D23 · 2026-12-10 · B3 waits for a real dropped command; B1 goes first

**Decision.** No retype of any kind for now: B3 stays open until a real
wrapper log shows `got no reaction`, and B1 is the next backlog item.
**Why.** Probes (B3) show Claude Code writes a prompt's transcript entry
only after its `UserPromptSubmit` hooks return, and a `/compact` entry
only after compaction ends. At the deadline "absent" therefore also means
"a hook or a compaction still running", so the transcript never gives the
positive "not received" D16 requires (I3, I5). No real log has a drop
yet, so there is no evidence the gap costs anything; B1 is a known gap in
I1. **Rejected.** Retyping messages only (the same hook lag defeats it);
a status-line context drop as receipt for `/compact` (changes D16 on no
evidence). **Source.** User, 2026-12-10: "make the decisions for me";
the B3 probes.

## D22 · 2026-12-09 · Poweroff: environment-only opt-in, logind asked by busctl, own slot

**Decision.** `CLAUDE_AUTOPILOT_POWEROFF` is read from the environment
only, never from `~/.config/claude-autopilot/config`; `--allow-poweroff`
is removed from claude's arguments. logind's `CanPowerOff` is asked with
`busctl` as a child with a 2 s limit, and the `request poweroff` reply
waits for the answer (one such reply at a time). A poweroff does not take
the request slot: a compact request leaves it pending. A key stops the
countdown until the next Idle. **Why.** D9's opt-in is per launch; a line
in a file Claude can write would make it permanent. Asking logind from the
wrapper, not from the CLI, works from a sandboxed Bash that reaches only
the control socket (D15), and keeps the loop from blocking; 2 s fits the
CLI's 3 s deadline. A handoff compaction before the poweroff is the
normal end of a night, so it must not drop the poweroff. A key at the
keyboard means someone is there: fail safe (I5). **Rejected.** The CLI
asking logind and sending the answer (the sandbox may block the system
bus); checking once at start (the answer changes when another user logs
in); a blocking call on the loop. **Source.** `specs/autopilot.md`
"Poweroff" was silent on these when M5 opened; probe: `busctl …
CanPowerOff` printed `s "yes"` (systemd 255).

## D21 · 2026-12-09 · M4 lessons: probe external claims, replay captures, consistent live prompts

**Decision.** Three rules: the `spec` skill requires an Interactions claim
about an external tool to name its probe and version or be marked
unverified, with a probe task at milestone open; the `pitfalls` skill
gains "the screen grid must be checked against a real long capture" and
"live-check prompts never forbid what a later step asks for". **Why.**
M4's spec built on "a switch takes effect on the next message", the
user's observation, never probed; the account-move dialog surfaced only
in the live run and cost two tasks. The screen model's missing scroll
region failed no test and showed only in a replay. A contradictory
prompt failed a live check for a reason not the wrapper's. **Rejected.**
A rule in `AGENTS.md` (these govern specs and live checks, not every
task); committing a capture as a test fixture (it holds the user's
emails). **Source.** User, 2026-12-09, M4 lessons: "Select what you
recommend".

## D20 · 2026-12-09 · The wrapper answers Claude Code's account-move dialog

**Decision.** After a switch the wrapper made, Claude Code (2.1.340) meets
the next message with "This session belongs to another account" (Exit
Claude Code, the default; Change login; Copy to <new> and continue;
Continue, and don't ask again for <old> → <new>), stored per directed
pair in `~/.claude.json` `approvedAccountMoves`. The wrapper answers it:
only right after its own switch, only when the dialog names that switch
(old → new), it moves the selection to "Continue, and don't ask again"
and confirms it; on anything it does not match it types nothing more and
logs a failure (I5). Never Esc (it exits) and never Enter on another
option. **Why.** Unattended, the dialog would hold the session all night;
the user chose to have the wrapper answer it. **Rejected.** Pre-approving
every pair by hand, the wrapper reading `approvedAccountMoves` (an
undocumented file); switching only between sessions (drops most of M4).
**Source.** M4 T7 live run (`.tmp/logs/live-switch-latest.log`, the
pty capture in `$TMPDIR/claude-autopilot-live/pty.out`); user,
2026-12-09: "Wrapper answers it (Recommended)".

*Probed (M4 T7a, 2026-12-09).* Confirming that option opens a second
dialog, "Continue this session as <B>?" (Continue; Go Back, selected
first); after it Claude Code sends the held message itself. Each key
redraws only changed cells, so the wrapper keeps a screen grid fed all
output (own code, no terminal-emulator crate: the subset Claude Code's
renderer uses is small, and a mismatch fails safe). The dialog's "Started
as" is matched against every account the wrapper saw the session on,
since after a second switch it may still name the first.

## D19 · 2026-12-09 · The rate-limit probe waits for a real limit

**Decision.** M4 closes without the exit gate's probe that
`StopFailure(rate_limit)` fires under the wrapper's
`autoContinueAtUsageLimit: false`; B2 stays open and the first real limit
hit under the wrapper answers it (its log line `rate limit hit on
account N`, or its absence followed by Claude Code continuing by
itself). The live check covers the real switch only (`scripts/live-check
--warn-at N switch`). **Why.** No account was at its limit, and getting
one there means burning an account's quota on purpose and leaving it
unusable until the reset. **Rejected.** Burning account quota with a
scripted loop; keeping M4 open until a limit hits in normal use.
**Source.** User, 2026-12-09, at M4's T7: "Defer to the first real limit
(Recommended)"; "Yes, switch to 1 and back (Recommended)".

## D18 · 2026-12-09 · Limits settled at M4's opening

**Decision.** The current account is read with `cswap status --json
--offline` at start and again at each account check, inside the switch
lock; a different account there is a switch the wrapper did not make.
cswap runs as child processes with time limits (status 10 s, list and
switch 60 s) and a 1 MiB output cap; any failure is a failure notice and
no action. The switch lock is a non-blocking `flock` retried every 1 s
for 2 min. The continue and wake texts do not change after a switch or a
limit wait; a `--then wait` wake waits for a limit wait to end. Only
`server_error` and `unknown` are retried as transient; every other
`StopFailure` value, documented or new, is logged only. A `rate_limit`
failure while Compacting restarts the limit flow with the same request.
**Why.** Snapshots carry no account identity, so "figures stop matching"
cannot be decided; the offline status read is local (no quota polling,
I4) and exact. A blocking cswap or lock would stall the relay (I6).
Retrying an error the wrapper does not know could loop on a hard failure
(I5). **Rejected.** Detecting switches from snapshot figures; an extra
sentence in the continue message naming the account (Claude can ask
`status`); treating unknown error values as transient. **Source.** M4
opening, cswap 0.3.2 probed (task file notes); Claude Code's hooks
reference for the `StopFailure` values.

## D17 · 2026-12-09 · Live checks run from a script

**Decision.** Milestone live checks run `scripts/live-check`, which
drives a real Claude Code session in a pty and checks what the wrapper
typed; timing-dependent behaviour gets a live run before its milestone
closes (`pitfalls` skill). **Why.** The M3 live check found a bug no test
could: the fake claude's event order is our guess, and Claude Code
reports the `/compact`'s `prompt_id` later than we assumed. A script
makes the run cheap to repeat (six minutes, a few Haiku turns) and
carries its traps (the trust dialog's "No, exit" default, D11) so they
are paid once. **Rejected.** A hand-run session each milestone (slow,
each run repeats the same startup mistakes); modelling more of Claude
Code in the fake (still a guess). **Source.** User, 2026-12-09, M3
lessons: "go ahead" on the recommended script and pitfall entry.

## D16 · 2026-12-09 · No retype; request paths from the CLI's cwd

**Decision.** A typed `/compact` or message that gets no reaction is
logged, noticed and dropped, never typed again. Relative paths in
`request` are resolved by the CLI against its own working directory and
sent absolute. Also settled at M3's opening: a hook's output travels in
the wrapper's reply (`print`); the wrapper reads `.claude/aw/config` as
`KEY=value` lines and never sources it. **Why.** A retype needs proof the
first one was lost, and the only proof is Claude Code's transcript, an
undocumented format: guessing risks a double `/compact` (I3, I5). Claude
writes paths as shell arguments, so the shell's directory is what it
means; Claude's Bash may have `cd`'d away from the session's cwd.
**Rejected.** The transcript check (kept as B3); the session's cwd from
hook events. **Source.** User, 2026-12-09, at M3's opening: "Never retype
(Recommended)", "The CLI's cwd (Recommended)".

## D15 · 2026-12-09 · Live probe: sandboxed Bash reaches the socket; status line runs under sh

**Decision.** Keep the design as specified: the runtime directory in
`sandbox.network.allowUnixSockets` lets a sandboxed Bash reach the control
socket on Linux, and the user's status line command runs through `sh -c`.
**Why.** Live probe in a wrapped Claude Code 2.1.340 session with the
sandbox enabled through the user's own `--settings` (merged by the
wrapper): Claude ran `claude-autopilot status` with the Bash tool, sandbox
on, and got the status block (exit 0). A probe `statusLine` command run by
plain Claude Code found itself in `/bin/sh` (dash), child of `claude`, so
the wrapper's `sh -c` is the same shell. The same session showed the turn
state from hooks (SessionStart → Settling → Idle, UserPromptSubmit → Busy,
Stop → Settling → Idle 3 s later), the user's status line unchanged, and
an idle wrapper at 2.6 MB RSS with no CPU time over 60 s (I6). Seen on the
way: the first snapshot of a session has no `rate_limits` and no
`prompt_id` (both arrive later) and `current_usage` is null before the
first request, so those read as unknown, as the spec allows.
**Rejected.** Nothing changed. **Source.** M2 T7/T8, user's live run
2026-12-09.

## D14 · 2026-12-09 · Library errors written by hand, no thiserror

**Decision.** Each library crate's error enum implements `Display` and
`std::error::Error` by hand (`HookError`, `ProtocolError` in the core);
AGENTS.md says so. **Why.** `thiserror` pulls in proc-macro2, quote and
syn, the same build weight the user declined for serde (derive); the
enums are small and the impls a few lines each. **Rejected.** `thiserror`:
heavier build for little code saved. **Source.** User, 2026-12-09: "Do
what's best", asked whether to keep hand-written impls or add thiserror.

## D13 · 2026-12-09 · Client subcommands win; status finds wrappers; status line not delayed

**Decision.** A first argument `hook`, `statusline`, `status` or `request`
runs that client subcommand even inside a session; only
`CLAUDE_AUTOPILOT=off` overrides it. So with the alias, `claude status` is
the wrapper's status, not a session with that one-word prompt (`\claude
status` gives the session). `status` outside a session asks every socket in
the runtime directory. The status line starts the user's command before
sending the snapshot, so the wrapper can never delay it. Hook commands use
the wrapper's absolute path. Messages are at most 64 KiB (clients send
only the fields used, never tool input or output) and at most 16
connections are open at once. **Why.** Hooks must reach this binary under
the alias's name without starting a session; a one-word prompt equal to a
subcommand name is rare and has two escapes. A user asking for status from
another terminal has no `CLAUDE_AUTOPILOT_SOCK`. The status line is
visible on every refresh, so any latency the wrapper added would break I1.
**Rejected.** Hidden names (`__hook`): the spec and README already promise
`claude-autopilot status`, and hooks need no secrecy. A pid file per
wrapper for discovery: the socket names carry the pid already. Forwarding
raw hook JSON: a `PostToolUse` payload holds the whole tool output, which
would break the 5 MB RSS bound (I6).
**Source.** M2 opening (T1), spec silent on all four; agent guide moved to
M3 by the user, 2026-12-09.

## D12 · 2026-12-09 · Public repository; installer and release pulled forward from M5

**Decision.** The repository is public. `install.sh` (curl | sh, as cswap)
and a tag-triggered release workflow publishing one static musl binary
(`claude-autopilot-linux-x86_64`) land now, after M1, instead of in M5.
Licence: `MIT OR Apache-2.0`, as `Cargo.toml` already declared.
**Why.** The user wants it installable the way cswap is; the pass-through
wrapper is safe to run (it acts on nothing yet). **Rejected.** Waiting for
M5: the user asked now. `cswap`-style `upgrade` command: rerunning the
installer updates, and the wrapper passes every argument to claude, so it
has no subcommand namespace of its own before M2. **Source.** User,
2026-12-09: "make the repo public. Add instruction in Readme.md on how to
install it like what we did in ../cswap."

## D11 · 2026-12-09 · M1 probe results (Claude Code 2.1.340)

**Decision.** The design stands; the probe fixed these details. Hooks from
`--settings` and from the project both run (merged), so hooks stay in
`--settings`, no `--plugin-dir`. A `--settings` `statusLine` replaces the
user's, so the wrapper runs the user's command itself (as specced). The
`PreCompact` hook's stdout is used as the instructions of a bare typed
`/compact` (a token it asked for appeared in the summary). Typed `/compact`
then `\r` 700 ms later runs the built-in command even with a project
command `/compact-probe` in the menu (exact match is highlighted first),
and fires no `UserPromptSubmit`: its receipt is `PreCompact(manual)`, then
`SessionStart(compact)` and `PostCompact`. A typed message submits with
the text then `\r` 500 ms later. Ctrl-U (`0x15`) clears a half-typed line
(Claude Code shows "ctrl+y to paste deleted text"). The status line JSON
has no `vim` key with Vim mode off; right after a compaction
`context_window.current_usage` and `used_percentage` are `null`. A
background shell finishing starts a turn whose `UserPromptSubmit` prompt
begins `<task-notification>`; `Stop.background_tasks` lists running tasks
with `status`. A new folder's trust dialog (default "No, exit") comes
before `SessionStart`. `/exit` → exit status 0. **Why.** Measured, not
assumed (M1 exit gate). **Rejected.** `--plugin-dir` for hooks (not
needed). **Not probed** (moved): sandboxed Bash reaching the socket (M2,
needs the socket); `StopFailure(rate_limit)` with
`autoContinueAtUsageLimit: false` (M4, needs a limited account); the
`vim` key with Vim mode on; Ctrl-U on a multi-line draft. **Source.** M1
T5/T6 probe in a scratch project, haiku, driven through a pty, hooks
logging to a file.

## D10 · 2026-12-09 · Spec review: what changed and why

**Decision.** From the adversarial review of `specs/autopilot.md` (40
findings): `Stop` leads to a 3 s Settling state, not Idle (parallel Stop
hooks and the wrapper's own block can continue the turn); events with
`agent_id` never change state or receive notices; Busy also ends on
`idle_prompt` and on Esc/Ctrl-C; a dirty input line is cleared before
typing; no blind retries (only when the transcript proves non-delivery);
one pending request slot; a `--then wait` wake is not cancelled by other
turns; waits use a pidfd passed at request time and a 12 h default
timeout; Compacting times out after 10 min; auto compaction gets the
pending or fallback instructions; limit handling is bounded (6 switches an
hour, 3 cycles) and serialized by a per-user lock; Claude Code's own
auto-continue at the limit is off in the wrapper's settings. **Why.** Each
was a concrete sequence that typed into a running turn, missed a wake-up
or looped all night. **Rejected.** Keeping `Stop` = Idle with retries on
timeout (the review showed both type twice). **Source.** M1 T1 review,
2026-12-09; findings not adopted: none dropped, some (Ctrl-Z) moved to B1.

## D9 · 2026-12-09 · Poweroff needs an opt-in at launch

**Decision.** `request poweroff` is refused unless the session was started
with `--allow-poweroff` or `CLAUDE_AUTOPILOT_POWEROFF=1`. **Why.** Text
Claude reads overnight (a page, a file, an issue) could lead it to ask for
a poweroff the user never wanted; the user decides at launch, Claude only
decides when. **Rejected.** Trusting Claude's request alone; allowing it
when the user's own keystrokes contained "poweroff" (magic, easy to trip).
**Source.** User, 2026-12-09, choosing "Opt-in at launch" when asked.

## D8 · 2026-12-09 · CI is one minimal job on pushes to main

**Decision.** One workflow, one Linux job (fmt, clippy, tests), on push to
`main` with docs and plans ignored, `concurrency` cancel and a 15-minute
timeout. No `pull_request` trigger, no matrix, no musl release build in CI
(that comes with the tag-only release workflow in M5); rustdoc and
`cargo deny` stay in the local release lane. **Why.** The user is on GitHub
Free and this repository is private: Actions minutes are a monthly quota.
**Rejected.** The first workflow (two jobs: checks plus a musl release
build, also on pull requests). **Source.** User, 2026-12-09: "github runner
quota is important, we need to keep the workflows as minimal as possible and
we should run as less there as possible"; the same rule went into
agentic-workflow's template.

## D7 · 2026-12-09 · One audited unsafe module for the pty

**Decision.** The workspace lint is `unsafe_code = "deny"` (was `forbid`);
the single exception is the pty spawn module, `#[allow(unsafe_code)]` on the
`pre_exec` closure that calls `setsid` and `TIOCSCTTY`, with a SAFETY
comment, and only async-signal-safe calls after fork. **Why.** The session
must have the pty as its controlling terminal (job control, `SIGWINCH`,
`/dev/tty`); std's `pre_exec` is the only way and it is unsafe. One audited
block keeps the binary small and dependency-free there. **Rejected.**
`portable-pty` (more dependencies, larger binary for the same few calls);
`setsid --ctty` from util-linux (an extra process and an external
dependency at every launch). **Source.** User, 2026-12-09, choosing "One
audited unsafe" when asked.

## D6 · 2026-12-09 · Own repository, scaffolded with agentic-workflow

**Decision.** `~/Projects/claude-autopilot`, created with `aw new`, on GitHub
as `ibrahimthecosmic/claude-autopilot` (private), CI building and testing on
every push. **Why.** It is a tool of its own with its own release cycle; it
is also the first real use of `aw new`. **Rejected.** A folder inside
agentic-workflow (that repo is shell and templates; a Rust crate with CI does
not belong there). **Source.** User, 2026-12-09: "initialize a repository,
with github CI to build the project, and docs on how to use it. You can use
my ibrahimthecosmic gh login."

## D5 · 2026-12-09 · Rust, one binary, event loop on poll

**Decision.** Rust; one binary serves as wrapper, hook commands and status
line; the wrapper blocks in `poll` on the terminal, the pty, a signal pipe,
the control socket, pidfds and inotify, with a timeout only for the nearest
deadline. **Why.** The user wants it light: no idle CPU, a few MB of RSS,
hooks that start in about a millisecond instead of bash plus jq; Rust
matches cswap and pglive. **Rejected.** Go (GC and a larger runtime for no
gain), Python (interpreter start on every hook and status line run).
**Source.** User, 2026-12-09: "I would like the wrapper to be light … can/should
we do it using Rust or Golang?" then "go ahead with Rust".

## D4 · 2026-12-09 · Compact on the old account, then switch

**Decision.** At a usage notice: handoff, compaction, then `cswap switch`,
then continue. With no account available: compact, switch to the account
that becomes available first, wait for its reset, continue. Only when the
limit was already hit (`StopFailure` rate_limit) is the order switch then
compact, because compaction itself needs quota. **Why.** The prompt cache
belongs to the account: compacting after the switch would read the whole
context uncached on the new account. **Rejected.** Switch first always.
**Source.** User, 2026-12-09: "before hitting session limit the wrapper should
let you know, then compaction happens, then switch to an account that didn't
hit the session limit and continue … switch to the account that'll reset
sooner then just wait till the limit reset". Applies to the 5-hour and the
weekly all-models limit alike.

## D3 · 2026-12-09 · Quota from the status line, not the usage API

**Decision.** The wrapper's status line command forwards Claude Code's
status line JSON (`rate_limits.five_hour|seven_day.used_percentage`,
`resets_at`, `context_window`) to the wrapper and then runs the user's own
status line unchanged. `cswap list --json` runs only when choosing an
account. **Why.** The figures come with every response at no cost; polling
`/api/oauth/usage` risks 429 Too Many Requests. **Rejected.** Polling
`cswap list` every few minutes. **Source.** User, 2026-12-09: "Can the wrapper
extract the info out of the statusline, because if we call the API too many
times, we can hit 'Too Many Requests' error?"

## D2 · 2026-12-09 · Instructions through PreCompact, bare /compact typed

**Decision.** Claude hands its compaction instructions to the wrapper
(`claude-autopilot request compact`); the wrapper types `/compact` alone;
the `PreCompact` hook prints the instructions, which Claude Code uses as
the compaction instructions (stdout, ≤ 10,000 characters). **Why.** Typing
multi-line text into the TUI would submit at the first newline; the hook
route also covers automatic compaction. **Rejected.** Typing
`/compact <instructions>`. **Source.** Claude Code hooks reference
"PreCompact", checked 2026-12-09.

## D1 · 2026-12-09 · A pty wrapper aliased as claude

**Decision.** `claude-autopilot` runs the real `claude` under a pty and types
`/compact`, continue messages and nothing else. **Why.** Claude cannot run
`/compact` (built-in commands are not reachable through the Skill tool), and
nothing else can send a command into a running session: cross-session
messages arrive as plain text, Remote Control needs a person on the phone or
web, `claude -p --resume` does not attach to a running session. **Rejected.**
Those three. **Source.** User, 2026-12-09: "we alias claude with a wrapper
binary that delegates everything to the actual claude binary so it supports
everything of claude CLI … the custom binary runs /compact with the
instruction, after compaction it tells you to continue."
